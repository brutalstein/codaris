#!/usr/bin/env python3
"""Does it hold? Damaged input, constant edits, kills while indexing, several clients, no room, every budget, one file and 50,000.

    python validation/harness/robustness.py --exe target/release/codaris [--only odd,edits,...] [--files 50000] [--out FILE]

Every part makes its own project in a new folder, asks the program as a client does, and compares what matters with an index made from nothing.
Exit code 1 when anything did not hold.
"""

from __future__ import annotations

import argparse
import json
import os
import random
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from mcp_client import McpProcess  # noqa: E402

POSIX = os.name == "posix"
SAMPLES = {
    "py": "import os\n\n\nclass Store:\n    def load_{n}(self, key):\n        return os.getenv(key)\n\n\ndef run_{n}():\n    return Store().load_{n}('a')\n",
    "ts": "export class Store {{\n  load_{n}(key: string) {{\n    return key;\n  }}\n}}\nexport function run_{n}() {{\n  return new Store().load_{n}('a');\n}}\n",
    "js": "function load_{n}(key) {{\n  return key;\n}}\nfunction run_{n}() {{\n  return load_{n}('a');\n}}\n",
    "rs": "pub struct Store;\nimpl Store {{\n    pub fn load_{n}(&self) -> u32 {{\n        1\n    }}\n}}\npub fn run_{n}() -> u32 {{\n    Store.load_{n}()\n}}\n",
    "go": "package store\n\ntype Store{n} struct{{}}\n\nfunc (s Store{n}) Load{n}() int {{\n\treturn 1\n}}\n\nfunc run_{n}() int {{\n\treturn Store{n}{{}}.Load{n}()\n}}\n",
    "java": "class Store{n} {{\n  int load_{n}() {{\n    return 1;\n  }}\n  int run_{n}() {{\n    return load_{n}();\n  }}\n}}\n",
    "kt": "class Store{n} {{\n    fun load_{n}() = 1\n}}\nfun run_{n}() = Store{n}().load_{n}()\n",
    "cs": "class Store{n} {{\n  int load_{n}() {{\n    return 1;\n  }}\n  int run_{n}() {{\n    return load_{n}();\n  }}\n}}\n",
    "c": "static int load_{n}(void) {{\n  return 1;\n}}\nint run_{n}(void) {{\n  return load_{n}();\n}}\n",
    "cpp": "struct Store{n} {{\n  int load_{n}() {{ return 1; }}\n}};\nint run_{n}() {{\n  return Store{n}{{}}.load_{n}();\n}}\n",
    "php": "<?php\nclass Store{n} {{\n  function load_{n}() {{\n    return 1;\n  }}\n}}\nfunction run_{n}() {{\n  return (new Store{n})->load_{n}();\n}}\n",
    "rb": "class Store{n}\n  def load_{n}\n    1\n  end\nend\n\ndef run_{n}\n  Store{n}.new.load_{n}\nend\n",
}
QUESTIONS = ["the store does not load the key after a restart", "how is the key loaded", "run_1", "callers of load_1", "tests for load_2"]


class Broken(AssertionError):
    pass


def must(holds: bool, what: str) -> None:
    if not holds:
        raise Broken(what)


class Room:
    """A project and a place for the index, both in a new folder."""

    def __init__(self, exe: Path) -> None:
        self.exe, self.root = exe, Path(tempfile.mkdtemp(prefix="codaris-robust-"))
        self.project, self.state = self.root / "project", self.root / "state"
        self.project.mkdir()
        self.state.mkdir()
        self.env = self.environment(self.state)

    @staticmethod
    def environment(state: Path) -> dict:
        names = ("HOME", "USERPROFILE", "XDG_CACHE_HOME", "XDG_DATA_HOME", "LOCALAPPDATA", "APPDATA")
        return {**os.environ, **{name: str(state) for name in names}}

    def write(self, name: str, text: str | bytes) -> Path:
        path = self.project / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(text if isinstance(text, bytes) else text.encode())
        return path

    def sources(self, count: int) -> None:
        kinds = list(SAMPLES)
        for number in range(count):
            kind = kinds[number % len(kinds)]
            self.write(f"part{number // 100}/file{number}.{kind}", SAMPLES[kind].format(n=number))

    def run(self, *args: str, env: dict | None = None, seconds: int = 300) -> subprocess.CompletedProcess:
        return subprocess.run([str(self.exe), *args], cwd=self.project, env=env or self.env, capture_output=True, text=True, encoding="utf-8",
                              errors="replace", timeout=seconds, stdin=subprocess.DEVNULL)

    def client(self) -> McpProcess:
        return McpProcess(self.exe, self.project, self.env)

    def answers(self, fresh: bool = False) -> list[str]:
        """What a set of questions gets, without times; `fresh` asks an index made from nothing."""
        env = self.environment(Path(tempfile.mkdtemp(dir=self.root))) if fresh else self.env
        out = []
        for args in (["search", "load_1"], ["find-symbol", "run_1"], ["context", QUESTIONS[0], "--json"], ["trace", "callers", "load_1"], ["architecture"]):
            done = self.run(*args, env=env)
            text = re.sub(r'"sync": \{.*?\}|\d+(\.\d+)? ?ms|\d+ changed', "", done.stdout, flags=re.S)
            out.append(f"{args[0]} {done.returncode} {text}")
        return out

    def close(self) -> None:
        if POSIX:
            subprocess.run(["chmod", "-R", "u+rwX", str(self.root)], check=False)
        shutil.rmtree(self.root, ignore_errors=True)


def stop(client: McpProcess) -> None:
    client.proc.kill()
    client.proc.wait(timeout=30)


def ask_all(client: McpProcess, name: str) -> None:
    """Every kind of question; an error is an answer, silence is not."""
    asked = [("codaris_context", {"task": q}) for q in QUESTIONS] + [
        ("codaris_search", {"query": "load key"}), ("codaris_find_symbol", {"name": "run_1"}), ("codaris_architecture", {}), ("codaris_overview", {}),
        ("codaris_trace", {"relationship": "callers", "symbol": "load_1"}), ("codaris_trace", {"relationship": "impact", "symbol": "load_1"}),
        ("codaris_symbols", {"path": name}), ("codaris_impact", {"path": name}), ("codaris_investigate", {"from": "run_1", "to": "load_1"})]
    for tool, args in asked:
        _, text, seconds, _ = client.call_tool(tool, args, timeout=120)
        must(text not in ("", "null"), f"{tool} {args} got no answer")
        must(seconds < 60, f"{tool} took {seconds:.0f} s")
        must("panicked" not in text and str(client.proc.args[0]) not in text, f"{tool} showed its inside: {text[:200]}")
    must(client.proc.poll() is None, "the server stopped")


def odd(room: Room) -> dict:
    """Input that no compiler would take."""
    room.sources(24)
    rng = random.Random(1)
    for kind, text in SAMPLES.items():
        whole = text.format(n=1)
        room.write(f"broken/cut.{kind}", whole[: len(whole) // 2])
        room.write(f"broken/open.{kind}", "{([\"'" * 400)
        room.write(f"broken/deep.{kind}", "(" * 20_000 + ")" * 20_000)
        room.write(f"broken/noise.{kind}", rng.randbytes(5_000))
        room.write(f"broken/one_line.{kind}", whole.replace("\n", " ") * 4_000)
        room.write(f"broken/crlf.{kind}", whole.replace("\n", "\r\n"))
        room.write(f"broken/mark.{kind}", b"\xef\xbb\xbf" + whole.encode())
        room.write(f"broken/utf16.{kind}", whole.encode("utf-16"))
        room.write(f"broken/latin.{kind}", ("// caf\xe9 \xfc\n" + whole).encode("latin-1"))
        room.write(f"broken/zero.{kind}", b"")
        room.write(f"broken/nul.{kind}", whole.encode() + b"\0\0\0")
        room.write(f"broken/shuffled.{kind}", "".join(rng.sample(whole, len(whole))))
    names = ["with space.py", "ünï-çödé.py", "日本語.py", "a'b.py", "-rf.py", "%s%n.py", "#x.py", "." * 3 + "x.py"]
    names += ['quo"te.py', "new\nline.py", "back\\slash.py", "star*.py"] if POSIX else []
    for name in names:
        room.write(f"names/{name}", SAMPLES["py"].format(n=7))
    secret = room.root / "outside.py"
    secret.write_text("def outside_secret_marker():\n    pass\n")
    if POSIX:
        (room.project / "loop").symlink_to(room.project)
        (room.project / "link.py").symlink_to(secret)
        (room.project / "linked").symlink_to(room.root)
        os.mkfifo(room.project / "pipe.py")
    done = room.run("index")
    must(done.returncode == 0, f"index failed: {done.stderr[-300:]}")
    client = room.client()
    try:
        ask_all(client, "broken/cut.py")
        for path in ["broken/deep.c", "names/ünï-çödé.py", "../outside.py", "/etc/passwd", "missing.py", "", "."]:
            _, text, _, _ = client.call_tool("codaris_symbols", {"path": path}, timeout=60)
            must("root:x" not in text and "outside_secret_marker" not in text, f"{path} left the project")
        _, text, _, _ = client.call_tool("codaris_search", {"query": "outside_secret_marker"}, timeout=60)
        must("def outside" not in text, "a link led out of the project")
        for line in [b"not json\n", b"{}\n", b"[]\n", b'{"jsonrpc":"2.0","id":9,"method":"no/such"}\n', b"\xff\xfe\n"]:
            client._write(line)
        time.sleep(0.2)
        while client.proc.poll() is None:
            answer = client._read(20)
            if answer is None or answer.get("id") == 9:
                break
        ask_all(client, "broken/noise.rb")
    finally:
        stop(client)
    must(room.answers() == room.answers(fresh=True), "the answers differ from those of a new index")
    return {"files": sum(1 for p in room.project.rglob("*") if p.is_file())}


def empty(room: Room) -> dict:
    must(room.run("index").returncode == 0, "an empty project")
    client = room.client()
    try:
        ask_all(client, "nothing.py")
        room.write("first.py", SAMPLES["py"].format(n=1))
        _, text, _, _ = client.call_tool("codaris_find_symbol", {"name": "run_1"}, timeout=60)
        must("first.py" in text, "the first file of a project was not found")
    finally:
        stop(client)
    return {}


def edits(room: Room) -> dict:
    """A server that lives through edits, moves and deletions always answers from what is there."""
    room.sources(60)
    rng, client, live, slowest = random.Random(2), room.client(), {}, 0.0
    try:
        for step in range(120):
            what = rng.choice(["new", "new", "change", "move", "delete"]) if live else "new"
            kind = rng.choice(list(SAMPLES))
            if what == "new":
                live[step] = room.write(f"edit/{step}/made{step}.{kind}", SAMPLES[kind].format(n=10_000 + step))
                target = step
            else:
                target = rng.choice(list(live))
                path = live[target]
                if what == "change":
                    path.write_text(path.read_text() + f"\n{'#' if path.suffix in ('.py', '.rb') else '//'} changed at step {step}\n")
                elif what == "move":
                    live[target] = path.rename(path.with_name(f"moved{step}{path.suffix}"))
                else:
                    path.unlink()
                    del live[target]
            _, text, seconds, _ = client.call_tool("codaris_find_symbol", {"name": f"run_{10_000 + target}"}, timeout=60)
            slowest = max(slowest, seconds)
            if target in live:
                must(live[target].name in text, f"step {step} ({what}): {live[target].name} was not found: {text[:200]}")
            else:
                must(f"made{target}" not in text and "/moved" not in text, f"step {step}: a deleted file is still there: {text[:200]}")
        ask_all(client, "part0/file0.py")
    finally:
        stop(client)
    must(room.run("index-check").returncode == 0, "the index is damaged")
    must(room.answers() == room.answers(fresh=True), "the answers differ from those of a new index")
    return {"steps": 120, "slowest_ms": round(slowest * 1000)}


def branches(room: Room) -> dict:
    """Hundreds of files change at once, back and forth."""
    git = ["git", "-c", "user.name=t", "-c", "user.email=t@example.com", "-C", str(room.project)]
    room.sources(240)
    for args in (["init", "-q", "-b", "one"], ["add", "-A"], ["commit", "-qm", "one"], ["checkout", "-qb", "two"]):
        subprocess.run([*git, *args], check=True, capture_output=True)
    for path in list(room.project.rglob("file*"))[::2]:
        path.write_text(path.read_text().replace("run_", "walk_").replace("load_", "fetch_"))
    for path in list(room.project.rglob("file*"))[1::7]:
        path.unlink()
    room.write("only/second.py", "def only_in_two():\n    return 2\n")
    for args in (["add", "-A"], ["commit", "-qm", "two"]):
        subprocess.run([*git, *args], check=True, capture_output=True)
    client, slowest = room.client(), 0.0
    try:
        for turn in range(12):
            branch = ("one", "two")[turn % 2]
            subprocess.run([*git, "checkout", "-q", branch], check=True, capture_output=True)
            _, text, seconds, _ = client.call_tool("codaris_find_symbol", {"name": "only_in_two"}, timeout=60)
            slowest = max(slowest, seconds)
            must(("second.py" in text) == (branch == "two"), f"turn {turn}: the answer is of the other branch")
    finally:
        stop(client)
    must(room.run("index-check").returncode == 0, "the index is damaged")
    must(room.answers() == room.answers(fresh=True), "the answers differ from those of a new index")
    return {"switches": 12, "slowest_ms": round(slowest * 1000)}


def kills(room: Room) -> dict:
    """Stopped at any moment of the first or a later indexing."""
    room.sources(1500)
    rng, killed = random.Random(3), 0
    for turn in range(14):
        process = subprocess.Popen([str(room.exe), "index"], cwd=room.project, env=room.env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(rng.uniform(0.005, 0.5))
        killed += process.poll() is None
        process.send_signal(signal.SIGKILL if POSIX else signal.SIGTERM)
        process.wait(timeout=60)
        for path in rng.sample(sorted(room.project.rglob("file*")), 40):
            path.write_text(path.read_text() + "\n\n")
    must(room.run("index").returncode == 0, "no index after the kills")
    must(room.run("index-check").returncode == 0, "the index is damaged")
    must(room.answers() == room.answers(fresh=True), "the answers differ from those of a new index")
    return {"kills": 14, "while_at_work": killed}


def clients(room: Room) -> dict:
    """Six servers on one project, asked at once while files change."""
    room.sources(400)
    failed: list[str] = []
    counts = [0] * 6

    def work(which: int) -> None:
        try:
            client = room.client()
            try:
                for turn in range(12):
                    for tool, args in (("codaris_context", {"task": QUESTIONS[turn % 5]}), ("codaris_find_symbol", {"name": f"run_{which}"}),
                                       ("codaris_trace", {"relationship": "callers", "symbol": "load_1"})):
                        _, text, _, wrong = client.call_tool(tool, args, timeout=120)
                        if wrong or "locked" in text or "busy" in text:
                            failed.append(f"client {which}: {text[:200]}")
                        counts[which] += 1
            finally:
                stop(client)
        except Exception as error:  # noqa: BLE001 - a thread must not die in silence
            failed.append(f"client {which}: {error!r}")

    threads = [threading.Thread(target=work, args=(n,)) for n in range(6)]
    for thread in threads:
        thread.start()
    step = 0
    while any(thread.is_alive() for thread in threads):
        room.write(f"more/new{step % 50}.py", SAMPLES["py"].format(n=20_000 + step))
        step += 1
        time.sleep(0.02)
    must(not failed, f"{len(failed)} failed: {failed[:2]}")
    must(room.run("index-check").returncode == 0, "the index is damaged")
    must(room.answers() == room.answers(fresh=True), "the answers differ from those of a new index")
    return {"clients": 6, "questions": sum(counts), "edits": step}


def budgets(room: Room) -> dict:
    """No answer is longer than it was allowed to be."""
    room.sources(240)
    client, asked = room.client(), 0
    long = "\n".join(QUESTIONS) + "\n" + "the key is lost when the store restarts and load returns nothing " * 20
    try:
        for budget in (1, 200, 201, 333, 500, 1000, 2000, 5000, 8000, 10**9):
            for task in [*QUESTIONS, long]:
                payload, text, _, wrong = client.call_tool("codaris_context", {"task": task, "budget_tokens": budget, "format": "json"}, timeout=60)
                if wrong:
                    must(budget in (1, 10**9), f"{budget}: {text[:200]}")
                    continue
                must(payload is not None, f"{budget}: no JSON")
                must(payload["used_tokens_estimate"] <= payload["budget_tokens"], f"{payload['used_tokens_estimate']} tokens of {payload['budget_tokens']}")
                _, text, _, _ = client.call_tool("codaris_context", {"task": task, "budget_tokens": budget}, timeout=60)
                must(len(text) <= 4 * budget, f"{len(text)} characters for {budget} tokens")
                asked += 1
    finally:
        stop(client)
    return {"answers": asked}


def walls(room: Room) -> dict:
    """A project that cannot be written to, a place for the index that cannot, and no room on the disk."""
    room.sources(120)
    if not POSIX:
        return {"skipped": "needs POSIX permissions"}
    out = {}
    before = {p: p.stat().st_mtime_ns for p in room.project.rglob("*")}
    subprocess.run(["chmod", "-R", "a-w", str(room.project)], check=True)
    must(room.run("index").returncode == 0, "a read-only project")
    must({p: p.stat().st_mtime_ns for p in room.project.rglob("*")} == before, "the project was written to")
    # Files of more than half a megabyte cannot be written: the index does not fit.
    limited = f"ulimit -f 512; trap '' XFSZ; exec '{room.exe}' index"
    small = Room.environment(room.root / "small")
    done = subprocess.run(["sh", "-c", limited], cwd=room.project, env=small, capture_output=True, text=True, timeout=120)
    must("panicked" not in done.stderr, f"no room: {done.stderr[-300:]}")
    must(done.returncode == 0 or done.stderr.strip() != "", "no room, and not a word about it")
    out["no_room"] = done.returncode
    must(room.run("index", env=small).returncode == 0, "no index once there is room again")
    must(room.run("index-check", env=small).returncode == 0, "the index is damaged after it ran out of room")
    if os.geteuid() != 0:
        locked = room.root / "locked"
        locked.mkdir()
        locked.chmod(0o500)
        done = room.run("index", env=Room.environment(locked))
        must(done.returncode != 0 and "panicked" not in done.stderr, "a place that cannot be written to")
    else:
        out["locked_place"] = "skipped as root"
    return out


def damaged(room: Room) -> dict:
    """Bytes of the index changed or cut off: a word about it or a new index, never a wrong answer or a crash."""
    room.sources(240)
    good, rng, seen = room.answers(), random.Random(4), {"rebuilt": 0, "said": 0}
    for turn in range(40):
        index = next(room.state.rglob("index.sqlite3"))
        data = bytearray(index.read_bytes())
        if turn % 3 == 0:
            data = data[: rng.randrange(len(data))]
        else:
            for _ in range(200):
                data[rng.randrange(0 if turn % 3 == 1 else 4096, len(data))] = rng.randrange(256)
        for other in index.parent.glob("index.sqlite3-*"):
            other.unlink()
        index.write_bytes(data)
        done = room.run("search", "load_1")
        must("panicked" not in done.stderr, f"turn {turn}: {done.stderr[-300:]}")
        must(done.returncode == 0 or "codaris forget" in done.stderr, f"turn {turn}: no word on what to do: {done.stderr[-200:]}")
        seen["rebuilt" if done.returncode == 0 else "said"] += 1
        must(room.run("forget").returncode == 0, "forget")
        must(room.answers() == good, f"turn {turn}: other answers after a new start")
    return seen


def large(room: Room, files: int) -> dict:
    room.sources(files)
    started = time.time()
    done = room.run("index", seconds=1200)
    first = time.time() - started
    must(done.returncode == 0, f"index failed: {done.stderr[-300:]}")
    client = room.client()
    try:
        client.call_tool("codaris_context", {"task": QUESTIONS[0]}, timeout=300)
        times = sorted(client.call_tool("codaris_context", {"task": q}, timeout=120)[2] for q in QUESTIONS * 3)
        room.write("late.py", "def written_late():\n    return 1\n")
        _, text, seconds, _ = client.call_tool("codaris_find_symbol", {"name": "written_late"}, timeout=120)
        must("late.py" in text, "a new file was not found")
    finally:
        stop(client)
    return {"files": files, "index_s": round(first, 1), "question_ms": round(times[len(times) // 2] * 1000), "after_edit_ms": round(seconds * 1000)}


PARTS = {"odd": odd, "empty": empty, "edits": edits, "branches": branches, "kills": kills, "clients": clients, "budgets": budgets, "walls": walls,
         "damaged": damaged}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--only")
    parser.add_argument("--files", type=int, default=0, help="also a project of so many files")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    exe, results = args.exe.resolve(), {}
    parts = [name for name in PARTS if not args.only or name in args.only.split(",")]
    for name in parts + (["large"] if args.files else []):
        room, started = Room(exe), time.time()
        try:
            found = large(room, args.files) if name == "large" else PARTS[name](room)
            results[name] = {"held": True, **found}
        except (Broken, OSError, subprocess.SubprocessError, RuntimeError, StopIteration, ValueError, KeyError) as error:
            results[name] = {"held": False, "why": f"{type(error).__name__}: {error}"[:600]}
        finally:
            room.close()
        results[name]["seconds"] = round(time.time() - started, 1)
        print(name, json.dumps(results[name], ensure_ascii=False), flush=True)
    if args.out:
        args.out.write_text(json.dumps(results, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
    return 0 if all(result["held"] for result in results.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
