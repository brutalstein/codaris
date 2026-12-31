"""Every call of a C or C++ project as clang resolves it, through libclang. usage: clang_oracle.py <root> <out.json> [compile_commands.json]"""
import ctypes as C, json, sys, os, re, subprocess
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path
LIB = "/usr/lib/llvm-18/lib/libclang.so.1"
class Str(C.Structure): _fields_ = [("data", C.c_void_p), ("flags", C.c_uint)]
class Cur(C.Structure): _fields_ = [("kind", C.c_int), ("xdata", C.c_int), ("data", C.c_void_p * 3)]
class Loc(C.Structure): _fields_ = [("p", C.c_void_p * 2), ("i", C.c_uint)]
class Rng(C.Structure): _fields_ = [("p", C.c_void_p * 2), ("b", C.c_uint), ("e", C.c_uint)]
class Type(C.Structure): _fields_ = [("kind", C.c_int), ("data", C.c_void_p * 2)]
VISIT = C.CFUNCTYPE(C.c_int, Cur, Cur, C.c_void_p)
def lib():
    l = C.CDLL(LIB)
    def f(n, r, *a): x = getattr(l, "clang_" + n); x.restype = r; x.argtypes = list(a)
    f("createIndex", C.c_void_p, C.c_int, C.c_int); f("getCString", C.c_char_p, Str); f("disposeString", None, Str)
    f("parseTranslationUnit", C.c_void_p, C.c_void_p, C.c_char_p, C.POINTER(C.c_char_p), C.c_int, C.c_void_p, C.c_uint, C.c_uint)
    f("disposeTranslationUnit", None, C.c_void_p); f("getTranslationUnitCursor", Cur, C.c_void_p)
    f("visitChildren", C.c_uint, Cur, VISIT, C.c_void_p); f("getCursorReferenced", Cur, Cur); f("getCursorDefinition", Cur, Cur)
    f("getCursorLocation", Loc, Cur); f("getCursorSpelling", Str, Cur); f("Cursor_isNull", C.c_int, Cur); f("getCanonicalCursor", Cur, Cur)
    f("getExpansionLocation", None, Loc, C.POINTER(C.c_void_p), C.POINTER(C.c_uint), C.POINTER(C.c_uint), C.POINTER(C.c_uint))
    f("getSpellingLocation", None, Loc, C.POINTER(C.c_void_p), C.POINTER(C.c_uint), C.POINTER(C.c_uint), C.POINTER(C.c_uint))
    f("getFileName", Str, C.c_void_p); f("getCursorUSR", Str, Cur); f("getCursorExtent", Rng, Cur); f("getRangeStart", Loc, Rng); f("getRangeEnd", Loc, Rng)
    f("isCursorDefinition", C.c_uint, Cur); f("getSpecializedCursorTemplate", Cur, Cur); f("getNumDiagnostics", C.c_uint, C.c_void_p)
    f("CXXMethod_isPureVirtual", C.c_uint, Cur)
    f("getCursorType", Type, Cur); f("getCanonicalType", Type, Type); f("getPointeeType", Type, Type)
    return l
FUNCS = {8, 21, 24, 25, 26, 30}  # function, method, constructor, destructor, conversion, function template
def one(job):
    root, path, args, cwd = job
    if cwd: os.chdir(cwd)
    l = lib(); root = root.rstrip("/") + "/"
    s = lambda x: (lambda v: (l.clang_disposeString(x), v)[1])((l.clang_getCString(x) or b"").decode("utf-8", "replace"))
    names = {}
    def place(loc, spell=False):
        f, ln, co, of = C.c_void_p(), C.c_uint(), C.c_uint(), C.c_uint()
        (l.clang_getSpellingLocation if spell else l.clang_getExpansionLocation)(loc, C.byref(f), C.byref(ln), C.byref(co), C.byref(of))
        if not f.value: return None
        if f.value not in names:
            n = os.path.realpath(s(l.clang_getFileName(f.value))); names[f.value] = n[len(root):] if n.startswith(root) else None
        n = names[f.value]
        return (n, ln.value) if n else None
    idx = l.clang_createIndex(0, 0)
    av = (C.c_char_p * len(args))(*[a.encode() for a in args])
    tu = l.clang_parseTranslationUnit(idx, path.encode(), av, len(args), None, 0, 0x200)
    if not tu: return path, [], {}, -1
    sites, defs = [], {}
    def cb(cur, parent, data):
        k = cur.kind
        if k in FUNCS and l.clang_isCursorDefinition(cur):
            at = place(l.clang_getCursorLocation(cur))
            if at:
                start = place(l.clang_getRangeStart(l.clang_getCursorExtent(cur)))
                defs[s(l.clang_getCursorUSR(cur))] = [at[0], (start or at)[1], at[1], s(l.clang_getCursorSpelling(cur))]
                stack.append(at)
                l.clang_visitChildren(cur, fn, None)
                stack.pop()
                return 1
            return 1
        if k == 103 and stack:  # call expression
            ref = l.clang_getCursorReferenced(cur)
            here = l.clang_getCursorLocation(cur); at, wr = place(here), place(here, True)
            # Written in the text itself, not made by a macro.
            if at and at == wr:
                name = s(l.clang_getCursorSpelling(cur))
                if l.clang_Cursor_isNull(ref) or ref.kind not in FUNCS: to = None
                else:
                    t = l.clang_getSpecializedCursorTemplate(ref)
                    if not l.clang_Cursor_isNull(t): ref = t
                    decl = place(l.clang_getCursorLocation(ref))
                    to = [s(l.clang_getCursorUSR(ref)), decl, s(l.clang_getCursorSpelling(ref)), bool(l.clang_CXXMethod_isPureVirtual(ref))]
                if name: sites.append([at[0], at[1], name, to, list(stack[-1]), k])
        # In a template what is built may depend on what the template is given: something is made here, and nobody can say what.
        if k in (9, 103, 134) and stack:  # variable, call, new
            here = l.clang_getCursorLocation(cur); at, wr = place(here), place(here, True)
            ty = l.clang_getCanonicalType(l.clang_getCursorType(cur))
            if k == 134: ty = l.clang_getCanonicalType(l.clang_getPointeeType(ty))
            if at and at == wr and ty.kind in (1, 26): sites.append([at[0], at[1], "", None, list(stack[-1]), k])
        return 2
    fn = VISIT(cb); stack = []
    l.clang_visitChildren(l.clang_getTranslationUnitCursor(tu), fn, None)
    # Two programs of one project may each have a function of this name: the one that this file sees is meant.
    for site in sites:
        if site[3] and site[3][0] in defs: site[3][1] = [True, *defs[site[3][0]]]
    n = l.clang_getNumDiagnostics(tu); l.clang_disposeTranslationUnit(tu)
    return path, sites, defs, n
def main():
    root, out = os.path.realpath(sys.argv[1]), sys.argv[2]
    jobs = []
    if len(sys.argv) > 3:
        for e in json.load(open(sys.argv[3])):
            args = e.get("arguments") or __import__("shlex").split(e["command"])
            keep, skip = [], False
            for a in args[1:]:
                if skip: skip = False; continue
                if a in ("-o", "-c", "-MF", "-MT", "-MQ"): skip = a != "-c"; continue
                if a in ("-MD", "-MMD", "-MP") or os.path.realpath(os.path.join(e["directory"], a)) == os.path.realpath(os.path.join(e["directory"], e["file"])) and not a.startswith("-"): continue
                keep.append(a)
            jobs.append((root, os.path.realpath(os.path.join(e["directory"], e["file"])), keep, e["directory"]))
    seen = {j[1]: j for j in jobs}
    alls, defs, bad = {}, {}, 0
    with ProcessPoolExecutor(4) as pool:
        for path, sites, ds, n in pool.map(one, seen.values()):
            bad += n != 0
            defs.update({k: v for k, v in ds.items()})
            for x in sites: alls.setdefault((x[0], x[1], x[2]), {}).setdefault(json.dumps(x[3]), x)
    rows = []
    for (f, ln, name), tos in sorted(alls.items()):
        got = [t for t in tos.values()]
        targets = []
        for t in got:
            if t[3] is None: targets.append(None)
            elif t[3][1] and t[3][1][0] is True: targets.append([t[3][1][1], t[3][1][2], t[3][1][4]])
            elif t[3][0] in defs: d = defs[t[3][0]]; targets.append([d[0], d[1], d[3]])
            # Known by its declaration alone: a pure virtual method, one that the compiler writes (`= default`), or one whose body no unit holds.
            elif t[3][1]: targets.append(["declared", *t[3][1], t[3][2], t[3][3]])
            else: targets.append("library")
        uniq = [json.loads(u) for u in sorted({json.dumps(t) for t in targets})]
        rows.append([f, ln, name, uniq, got[0][4]])
    json.dump({"files": sorted({r[0] for r in rows}), "units": len(seen), "with_diagnostics": bad, "defs": list(defs.values()), "sites": rows}, open(out, "w"))
    print(len(seen), "units", bad, "with diagnostics", len(rows), "sites", len(defs), "defs")
if __name__ == "__main__": main()
