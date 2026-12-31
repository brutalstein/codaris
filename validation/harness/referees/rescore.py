#!/usr/bin/env python3
"""The score of rivals.py counted a second time by other means, to catch a mistake in either: definitions come from Universal Ctags instead of
Tree-sitter, a caller's span from the tool that names it, and nothing is shared with rivals.py. Not every rule can be the same (Ctags knows no
overload signatures and misses some definitions), so the two agree within a point or two, not to the digit; `check` fails when they are further apart.

usage: rescore.py <repository> <referee.json> <out dir of rivals.py read>
       rescore.py check <points> <score of rivals.py> <score of this>"""
import json
import re
import subprocess
import sys
from bisect import bisect_right
from pathlib import Path

MADE = {"constructor", "__construct", "__init__", "initialize", "<init>"}


def last_word(name):
    name = (name or "").replace("`", "").removeprefix("r#")
    return re.sub(r"\s", "", name) if "operator" in name else re.split(r"\.|::", re.sub(r"<[^>]*>+$", "", name))[-1]


class Tags:
    def __init__(self, repository, files):
        self.by_name, self.spans, self.text, self.classes = {}, {}, {}, set()
        listed = "\n".join(sorted(files))
        done = subprocess.run(["ctags", "--output-format=json", "--fields=+neKs", "--kinds-C++=+p", "--map-C++=+.h", "-L", "-", "-f", "-"], cwd=repository, input=listed, capture_output=True, text=True,
                              errors="replace")
        for row in done.stdout.split("\n"):
            if not row.startswith("{"):
                continue
            tag = json.loads(row)
            kind = tag.get("kind", "")
            if re.search(r"func|method|constructor|subroutine|class|struct|interface|trait|enum$|object|prototype|record|module|singleton", kind):
                self.by_name.setdefault((tag["path"], last_word(tag["name"])), []).append(tag["line"])
                if re.search(r"func|method|constructor", kind):
                    self.spans.setdefault(tag["path"], []).append((tag["line"], tag.get("end")))
                else:
                    self.classes.add((tag["path"], tag["line"]))
        for table in (self.by_name, self.spans):
            for lines in table.values():
                lines.sort(key=lambda x: x if isinstance(x, int) else x[0])
        self.repository = repository

    def lines(self, file):
        if file not in self.text:
            try:
                self.text[file] = (self.repository / file).read_text(errors="replace").split("\n")
            except OSError:
                self.text[file] = []
        return self.text[file]

    def place(self, file, first, last, name):
        """The line of the definition's name: of the tags with that name, the first from `first` on, at most `last`."""
        lines = self.by_name.get((file, last_word(name)), ())
        at = bisect_right(lines, first - 1)
        return (file, lines[at]) if at < len(lines) and lines[at] <= last else (file, first)


def main(repository, referee, out):
    referee = json.loads(referee.read_text())
    tools = {p.stem: json.loads(p.read_text())["edges"] for p in sorted(out.glob("*.json")) if p.name != "score.json"}
    tags = Tags(repository, set(referee["files"]) | {e[4] for edges in tools.values() for e in edges})
    clang = {(f, a): n for f, a, _, n in referee.get("defs", ())} if "units" in referee else None
    calls, pairs, exact = {}, set(), referee.get("callers") == "exact"

    def told_by_clang(t):
        """`["declared", …]`: a method without a body stands for itself, and of other functions without one the referee says nothing."""
        if not (isinstance(t, list) and t and t[0] == "declared"):
            return t
        text = " ".join(tags.lines(t[1])[t[2] - 1:t[2] + 3]).split(";")[0]
        if t[4] or text.rstrip().endswith(("= 0", "=0", "= default", "= delete")):
            return t[1:4]
        return "?" if "(" in tags.lines(t[1])[t[2] - 1] else "library"

    for file, line, name, to, *more in referee["sites"]:
        many = [told_by_clang(t) for t in to] if isinstance(to, list) and to and isinstance(to[0], list) else [to]
        places = {tags.place(t[0], t[1], t[1] + 6, t[2] if len(t) > 2 and isinstance(t[2], str) and t[2] not in MADE else name)
                  for t in many if isinstance(t, list) and len(t) > 1 and isinstance(t[1], int) and t[0][0] not in ".</"}
        near = " ".join(tags.lines(file)[line - 1:line + 1])
        asked = clang is None or re.search(r"\b" + re.escape(name) + r"\s*[(<{]", near)
        known = "known" if places else "library" if "?" not in many and None not in many and (to == "library" or to == ["library"] or isinstance(to, list)) else "?"
        calls.setdefault(file, []).append((line, last_word(name) if asked else None, places, known))
        caller = more[0] if more else None
        if clang is not None and caller:
            name_there = clang.get(tuple(caller[:2]))
            if not name_there or name_there not in " ".join(tags.lines(caller[0])[caller[1] - 1:caller[1] + 1]):
                continue
        spans = tags.spans.get(file, ())
        at = bisect_right(spans, line, key=lambda s: s[0])
        inside = [s for s in spans[:at] if s[1] and s[1] >= line]
        owner = inside[-1][0] if inside else caller[1] if isinstance(caller, list) and at and spans[at - 1][0] >= caller[1] else None
        if not owner and at and not isinstance(caller, list) and (caller or not more or more[0] is None) and spans[at - 1][1] is None:
            owner = spans[at - 1][0]  # Ctags gives no ends for this language: the function that began last
        if exact:  # the referee says which function the call is in, with its first line
            owner = caller[1] if isinstance(caller, list) and any(caller[1] <= s[0] <= caller[1] + 6 for s in spans) else None
        if owner and asked and len(places) == 1:
            place = next(iter(places))
            made = name[:1].isupper() or name in ("this", "super", "new", "self", "static", "parent")  # looks like a constructor
            pairs.add((file, owner, line, (*place, made)))
    for list_ in calls.values():
        list_.sort(key=lambda c: c[0])
    result = {}
    for tool, edges in tools.items():
        right, wrong, told, seen = 0, 0, {}, set()
        for file, a, b, _, to, first, last, name, *_ in edges:
            target = tags.place(to, first, last, name)
            told.setdefault(file, []).append((a, b, target, (to, first, last)))
            if (file, a, target) in seen or file not in calls or (file, a) not in {(file, s[0]) for s in tags.spans.get(file, ())} and not any(a <= s[0] <= min(b, a + 6) for s in tags.spans.get(file, ())):
                continue
            seen.add((file, a, target))
            here = [c for c in calls[file] if a <= c[0] <= b]
            wide = last_word(name) in MADE or any(target[1] <= t[1] <= last and t[0] == to for c in here if c[1] == last_word(name) for t in c[2])
            words = [c for c in here if c[1] == last_word(name) or wide and c[1] and any(t == target for t in c[2])]
            if target in tags.classes and any(t[0] == to and first <= t[1] <= last for c in words for t in c[2]):
                right += 1  # the class for its constructor
            elif any(target in c[2] or first <= min((t[1] for t in c[2] if t[0] == to), default=0) <= first + 6 for c in words if c[2]) or \
                    wide and any(c[1] and target in c[2] for c in here):
                right += 1
            elif any(c[1] is None and target in c[2] for c in here) or any(c[3] == "?" for c in words) or \
                    (last_word(name) in MADE or target in tags.classes) and any(not c[1] and c[3] == "?" for c in here):
                continue
            elif words or not re.search(r"\b" + re.escape(last_word(name)) + r"\b", "\n".join(tags.lines(file)[a - 1:b])):
                wrong += 1
        asked, found = {(f, o, t) for f, o, _, t in pairs}, set()
        for file, owner, line, target in pairs:
            if any(a <= line <= b and (not exact or a <= owner <= a + 6 or owner <= a <= owner + 6) and (target[:2] == t or raw[0] == target[0] and raw[1] <= target[1] <= (raw[2] if t in tags.classes and target[2] else min(raw[2], raw[1] + 6))) for a, b, t, raw in told.get(file, ())):
                found.add((file, owner, target))
        precision, recall = right / max(right + wrong, 1), len(found) / max(len(asked), 1)
        result[tool] = {"precision": round(100 * precision, 1), "recall": round(100 * recall, 1), "f1": round(200 * precision * recall / max(precision + recall, 1e-9), 1)}
    return result


if __name__ == "__main__":
    if sys.argv[1] == "check":
        one, two = (json.loads(Path(p).read_text()) for p in sys.argv[3:5])
        far = [(t, k, one[t][k], two[t][k]) for t in one for k in ("precision", "recall") if abs(one[t][k] - two[t][k]) > float(sys.argv[2])]
        sys.exit("\n".join(map(str, far)))
    print(json.dumps(main(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))))
