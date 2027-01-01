#!/usr/bin/env python3
"""Call graphs of several tools against a compiler's, on the same projects.

usage: rivals.py read  <repository> <out dir> [--codegraph <bin>] [--repowise <bin>] [--codaris <example `systems`, or `links` for TypeScript, JavaScript and Python>]
       rivals.py score <repository> <referee.json> <out dir> [--show <tool>]

A tool's graph is a set of edges: a function (file, first and last line) calls a function (file, first and last line). It is read from the tool's
own database after its own full index, so no display limit counts against it. `read` indexes a copy; the repository is only read.

Rules. They are strict and the same for every tool; no tool's own output says what is asked or counted.
truth       a call that the referee binds to one definition of the project, inside a named function. Which function a line is in, and which definition a
            line belongs to, comes from a plain Tree-sitter parse (outline.py); in C, C++ and Kotlin, where that parse misses functions, from the compiler as well.
            Bodies that a macro makes a function of (`TEST_CASE("…") {`) have no name to tell and are left out.
edge        a function and a definition that it calls, counted once. A call in a nested function may be told of any function around it.
right       the very definition the referee names. The class stands for its constructor. Signatures of one TypeScript or Python function are one definition.
recall      of the edges the referee has, those the tool has.
precision   of the tool's edges that can be judged, those that are right. Wrong is another function, also an overload of the right one, a library's
            function taken for the project's, and a function that nothing in the caller names. An edge is left out only when the referee does
            not know where a call of that name in the caller leads, when the caller names the target without calling it (a reference), when the
            compiler makes the call or the constructor by itself, or when the caller is no function or no file of the referee's, or the target is a constant or a file. How many are left out is told for each tool.
lenient     precision when an overload of the right function counts as right. Told apart, never the main number.
rescore.py counts all of it again in another way; test_call_scoring.py holds both to small projects with known answers."""
import argparse, collections, functools, json, os, re, shutil, sqlite3, subprocess, tempfile, time
from pathlib import Path

from outline import Outline, bare, ending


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
    # A constructor call is an edge of its own kind there.
    rows = db.execute("select source,target,max(cast(json_extract(metadata,'$.confidence') as real)) from edges where kind in ('calls','instantiates') group by 1,2")
    return [nodes[a] + nodes[b] + (sure,) for a, b, sure in rows if a in nodes and b in nodes]


def repowise(exe, at, home):
    # It reads the history of every file for other answers; calls do not come from there.
    shutil.rmtree(at / ".git", ignore_errors=True)
    run([exe, "init", "--no-prose", "-y", "--no-hook", "--no-editor-setup", "--no-claude-md", "--embedder", "mock", "."], at, home)
    db = sqlite3.connect(at / ".repowise/wiki.db")
    rows = db.execute("select node_id,file_path,start_line,end_line,name from graph_nodes where start_line is not null and file_path is not null")
    nodes = {i: (f, a, b or a, re.split(r"\.|::", n or "")[-1]) for i, f, a, b, n in rows}
    rows = db.execute("select source_node_id,target_node_id,max(confidence) from graph_edges where edge_type='calls' group by 1,2")
    return [nodes[a] + nodes[b] + (sure,) for a, b, sure in rows if a in nodes and b in nodes]


def codaris(exe, at, home):
    """The last field: among how many definitions the call is told to be bound; the product calls it `possible` when there is more than one."""
    if exe.name == "links":
        run([exe, at, home / "links.json"], at, home)
        found = {}
        for kind, path, line, _, name, caller, to, first, last, target, sure, around, end in json.loads((home / "links.json").read_text())["links"]:
            if kind == "call" and caller:
                found[(path, caller, end, around or "", to, first, last, target)] = sure
        return [edge + (sure,) for edge, sure in found.items()]
    defs, edges = {}, {}
    rows = [row.split("\t") for row in run([exe, at, "--sites"], at, home).split("\n") if row]
    for part in rows:
        if part[0].startswith("#") and len(part) > 3:  # a name may run over lines where the source is odd
            defs[(part[0][1:], int(part[1]))] = (part[0][1:], int(part[1]), int(part[2]), part[3].split(".")[-1])
    for part in rows:
        if part[0].startswith("#") or len(part) < 6 or part[3] != "Known" or not part[5]:
            continue
        file, line = part[5].rsplit(":", 1)
        source, targets = defs.get((file, int(line))), [t for t in part[4].split(",") if t]
        for to in targets if source else ():
            path, first, last = to.rsplit(":", 2)
            edge = source + (path, int(first), int(last), defs.get((path, int(first)), (0, 0, 0, part[2]))[3])
            edges[edge] = min(edges.get(edge, 99), len(targets))
    return [edge + (among,) for edge, among in edges.items()]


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
            (out / f"{name}.json").write_text(json.dumps({"s": round(time.monotonic() - began, 1), "edges": sorted(found, key=str)}))


CONSTRUCTORS = {"constructor", "__construct", "__init__", "initialize", "<init>", "new"}
# What a call of a constructor can be written as, beside the name of the class.
AS_CONSTRUCTOR = CONSTRUCTORS | {"this", "super", "self", "static", "parent", "base", "class"}


class Project:
    """Which definition is meant by a line, for the referee and for every tool."""

    def __init__(self, repository):
        self.repository = repository

    @functools.lru_cache(None)
    def outline(self, file):
        try:
            data = (self.repository / file).read_bytes()
        except OSError:
            data = b""
        found = Outline(file, data)
        found.lines = data.decode("utf-8", "replace").split("\n")
        found.one = list(range(len(found.defs)))  # signatures stand for the function that they describe
        if ending(file) in (".ts", ".tsx", ".js", ".py"):
            last = {}
            for i in reversed(range(len(found.defs))):
                d = found.defs[i]
                described = not d.body if ending(file) != ".py" else re.search(r"@(\w+\.)?overload\b", "\n".join(found.lines[d.start - 1:d.head]))
                if d.kind == "function" and d.name:
                    if described and (d.name, d.parent) in last:
                        found.one[i] = last[d.name, d.parent]
                    else:
                        last[d.name, d.parent] = i
        return found

    def definition(self, file, first, last, name, caller=False):
        """`(file, number)` of the definition whose head the line is in; `(file, None, first, last, name)` where the parse shows none."""
        found, name = self.outline(file), bare(name or "")
        here = found.at.get(first, [])
        named = [i for i in here if found.defs[i].name == name]
        if not named and not here:  # a comment above belongs to what follows
            named = [i for i, d in enumerate(found.defs) if first < d.start <= last and d.name == name][:1]
        if name and not named and not caller and ending(file) == "C":
            here = []  # what a type only declares is not the type, and after a macro the plain parse can take one function for another
        # Two functions can start on one line, `open(done = () => {}) {`: without a name the one that ends there is meant.
        pick = named or [i for i in here if found.defs[i].end == last and found.defs[i].start >= first] or here
        return (file, found.one[pick[-1]]) if pick else (file, None, first, last, name)

    def get(self, place):
        return self.outline(place[0]).defs[place[1]] if place[1] is not None else None

    def constructor_of(self, place):
        """The class whose constructor it is."""
        d = self.get(place)
        if not d or d.kind != "function" or d.parent is None:
            return None
        around = self.outline(place[0]).defs[d.parent]
        return (place[0], d.parent) if around.kind == "type" and d.name in (CONSTRUCTORS - {"new"}) | {around.name} else None

    def builds(self, place):
        """Is it a type or a constructor? Behind a macro the plain parse may not know the class around, so its name is looked for."""
        name = place[4] if place[1] is None else self.get(place).name
        types = re.compile(r"\b(class|struct|union)\s+(\w+\s+)?" + re.escape(name or "?") + r"\b")
        return self.constructor_of(place) or (self.get(place) or [""] * 5)[4] == "type" or ending(place[0]) == "C" and any(map(types.search, self.outline(place[0]).lines))

    def same(self, truth, told):
        if truth[0] != told[0]:
            return False
        if truth[1] is None or told[1] is None:
            ours = truth[2] if truth[1] is None else self.get(truth).head
            first, last = told[2:4] if told[1] is None else (self.get(told).start, self.get(told).head)
            names = {truth[4] if truth[1] is None else self.get(truth).name, told[4] if told[1] is None else self.get(told).name}
            return first - 1 <= ours <= min(last, first + 5) and len(names) == 1
        return truth == told or self.constructor_of(truth) == told or self.constructor_of(told) == truth

    def names(self, place):
        d = self.get(place)
        if d is None:
            return {place[4]}
        owner = place if d.kind == "type" else self.constructor_of(place)
        return {d.name} | (AS_CONSTRUCTOR | {self.get(owner).name} if owner else set())


def truth_of(project, referee):
    """file: [(line, name, {definitions} | "library" | "?")] of the calls inside named functions."""
    sites, seen, exact = collections.defaultdict(list), {}, referee.get("callers") == "exact"
    clang = {(file, line): name for file, line, _, name in referee.get("defs", ())} if "units" in referee else None
    twins = twins_of(project, [f for f in referee.get("files", ()) if isinstance(f, str)])

    def written(caller):
        """A function that clang knows and whose name stands in the source; `TEST_CASE("…") {` makes one that has none, for no tool to tell."""
        name = clang.get(tuple(caller[:2]))
        return name and re.search(r"(?<!\w)" + re.escape(name) + r"(?!\w)", " ".join(project.outline(caller[0]).lines[caller[1] - 1:caller[1] + 1]))

    for file, line, name, to, *more in referee["sites"]:
        caller = more[0] if more else None
        inside = seen.get((file, line, str(caller) if exact else ""))
        if inside is None:
            defs = project.outline(file).defs
            if exact:  # said by the referee: a decorator and a default value belong to what is around the function
                here = [defs[i] for i in project.outline(file).at.get(caller[1], ()) if defs[i].name] if caller else []
                # `@Get("/orders")` above a method is run by its class, though the language server gives it to the method.
                inside = bool(here) and here[-1].kind == "function" and here[-1].start <= line <= here[-1].end
            else:
                around = [d for d in defs if d.start <= line <= d.end and d.name]
                inside = bool(around) and around[-1].kind == "function"
            seen[file, line, str(caller) if exact else ""] = inside
        if not inside and not (caller and (written(caller) if clang else ending(file) == ".kt" and hidden(project, (file, None, caller[1])))):
            continue
        # Calls that the compiler makes (a conversion, a loop over a range), or by the other name of a type, are not asked for.
        written_there = not clang or re.search(r"(?<!\w)" + re.escape(name) + r"\s*[(<{]", " ".join(project.outline(file).lines[line - 1:line + 1]))
        spelled, name = name, name if written_there else None
        to = [declared(project, t) if isinstance(t, list) and t[0] == "declared" else t for t in to] if isinstance(to, list) else to
        many = to if isinstance(to, list) and to and isinstance(to[0], list) else [to]
        places = {project.definition(t[0], t[1], t[1], t[2] if len(t) > 2 and t[2] else spelled) for t in many
                  if isinstance(t, list) and len(t) > 1 and isinstance(t[1], int) and not t[0].startswith(("../", "<", "/"))}
        if ending(file) in (".rs", ".go") and any(p[1] is not None and project.get(p).name != bare(spelled) for p in places):
            # The language server leads from `to_string()` to `fmt`, and from a function in a parameter to the function it is handed to.
            places, to = set(), "?"
        if any(halved(project, p) for p in places):
            places, to = set(), "?"
        for place in list(places) if twins else ():
            twin = own_twin(project, file, place, twins)
            if twin == "?":
                places, to = set(), "?"
                break
            if twin:
                places = places - {place} | {twin}
        library = to == "library" or to == ["library"] or (isinstance(to, list) and not places and "?" not in to and None not in to)
        sites[file].append((line, name and bare(name), places if places else "library" if library else "?"))
    return sites


NOTES = re.compile(r"@[\w.:]+(\s*\((?:[^()]|\((?:[^()]|\([^()]*\))*\))*\))?")


def opening(outline, d):
    """What a Kotlin definition says before its name, without the annotations."""
    return NOTES.sub(" ", " ".join(outline.lines[d.start - 1:max(d.start, d.head)]))


def halved(project, place):
    """Kotlin writes `expect fun now()` once and `actual fun now()` for every system: all are the function that is called, and the referee sees one of them."""
    if ending(place[0]) != ".kt":
        return False
    outline = project.outline(place[0])
    around = [d for d in outline.defs if d.start <= place[2] <= d.end] if place[1] is None else []
    at = place[1]
    while at is not None:
        around.append(outline.defs[at])
        at = outline.defs[at].parent
    # Where the grammar lost its way, the line itself says it.
    bare_line = outline.lines[place[2] - 1].split("(")[0] if place[1] is None and 0 < place[2] <= len(outline.lines) else ""
    return any(re.search(r"\b(expect|actual)\b", head) for head in [bare_line, *(opening(outline, d).split("(")[0] for d in around)])


def module(file):
    return file.split("/src/")[0] if "/src/" in file else None


def own_twin(project, caller, place, twins):
    """Two modules can each have the same function in the same package, and one program is made of either. Read together, the referee knows one of the two:
    the one in the module of the call is meant, and with none there it cannot be told. `None`: it is the only one."""
    if ending(place[0]) != ".kt" or place[1] is None:
        return None
    if module(caller) == module(place[0]):
        return None
    mine = signature(project, place)
    others = [p for p in twins.get(mine[:2], ()) if module(p[0]) != module(place[0])]
    near = [p for p in others if module(p[0]) == module(caller)]
    same = [p for p in near if signature(project, p) == mine]
    if len(same) == 1:
        return same[0]
    return "?" if near or any(signature(project, p) == mine for p in others) else None


def signature(project, place):
    outline = project.outline(place[0])
    names, at = [], place[1]
    while at is not None:
        names.append(outline.defs[at].name)
        at = outline.defs[at].parent
    package = next((line.split()[1] for line in outline.lines[:80] if line.startswith("package ")), "")
    d = outline.defs[place[1]]
    head = " ".join(outline.lines[d.start - 1:d.start + 12]) if d.kind == "function" else ""
    head = NOTES.sub(" ", head)
    depth, end = 0, 0
    for end, c in enumerate(head):
        depth += {"(": 1, ")": -1}.get(c, 0)
        if c == ")" and depth == 0:
            break
    return package, tuple(names), re.sub(r"\s+", "", head[:end])


def twins_of(project, files):
    out = collections.defaultdict(list)
    for file in files:
        if ending(file) == ".kt":
            for i, d in enumerate(project.outline(file).defs):
                if d.name and d.kind in ("function", "type"):
                    out[signature(project, (file, i))[:2]].append((file, i))
    return {k: v for k, v in out.items() if len(v) > 1}


def declared(project, target):
    """What clang knows by its declaration alone. A method without a body (`= 0`) and one that is written `= default` or `= delete` are the definition that a
    reader is led to; a constructor that nobody wrote is the compiler's; a function whose body no compiled file holds is left out, for the referee cannot place it."""
    _, file, line, name, pure = target
    head = " ".join(project.outline(file).lines[line - 1:line + 3])
    head = head[:head.find(";") + 1] or head
    if pure or re.search(r"=\s*(0|default|delete)\s*;", head):
        return [file, line, name]
    return "?" if "(" in project.outline(file).lines[line - 1] else "library"


def hidden(project, place):
    """A function that the plain parse does not see: behind a macro in C and C++, after a construct that Tree-sitter's Kotlin grammar does not read."""
    file, _, first = place[:3]
    outline = project.outline(file)
    if first <= 0 or ending(file) != ".kt":
        return first > 0 and ending(file) == "C"
    rows = range(first, min(first + 4, len(outline.lines) + 1))
    row = next((r for r in rows if re.search(r"\bfun\b", outline.lines[r - 1])), None)
    # The `fun` of a function that the parse does see is none; a lambda may stand just above one.
    return row is not None and not outline.at.get(row) and re.search(r"\bfun\b[^=]*\(", " ".join(outline.lines[row - 1:first + 3])) is not None


def score(repository, referee, out, show=None):
    referee, project, total = json.loads(referee.read_text()), Project(repository), {}
    sites = truth_of(project, referee)
    owners = collections.defaultdict(set)  # an edge of the referee: the functions around the call, and what it calls
    for file, calls in sites.items():
        for line, name, places in calls:
            if name and isinstance(places, set) and len(places) == 1:
                around = tuple(i for i, d in enumerate(project.outline(file).defs) if d.kind == "function" and d.name and d.start <= line <= d.end)
                owners[file, around or line].add(next(iter(places)))
    for path in sorted(out.glob("*.json")):
        if path.name == "score.json":
            continue
        data, count, has, judged = json.loads(path.read_text()), collections.Counter(), collections.defaultdict(set), set()
        for file, a, b, name, to, first, last, target, *_ in data["edges"]:
            source, told = project.definition(file, a, b, name, caller=True), project.definition(to, first, last, target)
            known = project.get(source)
            if known and known.kind != "function" or not known and not hidden(project, source):  # a class, a module: tools differ in what they put there
                count["caller is no function"] += 1
                continue
            if project.get(told) is None and not hidden(project, told):  # a constant, a file
                count["target is no function"] += 1
                continue
            if (source, told) in judged:
                continue
            judged.add((source, told))
            has[source].add(told)
            if file not in sites:
                count["file not judged"] += 1
                continue
            a, b = (known.start, known.end) if known else (a, b)
            here, names = [s for s in sites[file] if a <= s[0] <= b], project.names(told)
            of_name = [s for s in here if s[1] in names]
            meant = [s for s in here if isinstance(s[2], set) and any(project.same(t, told) for t in s[2])]
            if any(s[1] for s in meant):
                verdict = "right"
            elif meant:
                verdict = "not written as a call"
            elif any(s[2] == "?" for s in of_name):
                verdict = "referee does not know"
            elif of_name and all(s[2] == "library" for s in of_name) and (project.get(told) or [""] * 5)[4] == "type":
                verdict = "constructor that the compiler makes"
            elif any(isinstance(s[2], set) and any(project.names(t) & names and (t[0].rpartition("/")[0] == told[0].rpartition("/")[0]) for t in s[2]) for s in of_name):
                verdict = "overload"
            elif of_name:
                verdict = "wrong"
            elif "invoke" in names and any(s[2] == "?" for s in here):
                verdict = "referee does not know"  # `Schedule { … }` calls it without its name
            elif any(s[2] == "?" and not s[1] for s in here) and project.builds(told):
                verdict = "referee does not know"  # what a template builds of what it is given
            elif any(re.search(r"(?<!\w)" + re.escape(n) + r"(?!\w)", row) for n in names - AS_CONSTRUCTOR for row in project.outline(file).lines[a - 1:b]):
                verdict = "named, not called"
            elif referee.get("callers") == "exact" and any(re.search(r"@(\w+\.)*" + re.escape(n) + r"(?!\w)", row) for n in names for row in project.outline(file).lines[max(a - 12, 0):a]):
                verdict = "decorator above it"
            else:
                verdict = "nothing there names it"
            count[verdict] += 1
            if show == path.stem and verdict in ("overload", "wrong", "nothing there names it"):
                print(verdict, f"{file}:{a} {name} -> {to}:{first} {target}", [s[:2] + (str(s[2])[:90],) for s in of_name][:2], sep="\t")
        found = edges = 0
        for (file, around), targets in owners.items():
            told = set().union(*(has.get((file, i), ()) for i in around)) if isinstance(around, tuple) else \
                set().union(*(t for s, t in has.items() if s[0] == file and s[1] is None and s[2] <= around <= s[3]))
            edges += len(targets)
            found += sum(any(project.same(t, one) for one in told) for t in targets)
        right, wrong = count["right"], count["wrong"] + count["nothing there names it"]
        recall, precision = found / max(edges, 1), right / max(right + count["overload"] + wrong, 1)
        lenient = (right + count["overload"]) / max(right + count["overload"] + wrong, 1)
        total[path.stem] = {"edges": edges, "found": found, **count, "recall": round(100 * recall, 2), "precision": round(100 * precision, 2),
                            "f1": round(200 * recall * precision / max(recall + precision, 1e-9), 2), "lenient_precision": round(100 * lenient, 2), "index_s": data["s"]}
    if not show:
        print(json.dumps(total))


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    args.add_argument("what", choices=("read", "score"))
    args.add_argument("rest", nargs="+", type=Path)
    args.add_argument("--show")
    for tool in ("codegraph", "repowise", "codaris"):
        args.add_argument("--" + tool, type=Path)
    given = args.parse_args()
    if given.what == "read":
        read(given.rest[0].resolve(), given.rest[1].resolve(), {t: getattr(given, t) for t in ("codaris", "codegraph", "repowise") if getattr(given, t)})
    else:
        score(given.rest[0], given.rest[1], given.rest[2], given.show)
