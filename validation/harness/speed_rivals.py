#!/usr/bin/env python3
"""Index and answer times side by side: Codaris and Semble, each as the MCP server an agent talks to.

usage: speed_rivals.py --codaris <exe> --semble <exe> --questions <pairs dir> --out <json> <repository>...

Per repository: a new process with no index answers its first question (that includes the index), then the same warm server answers the reports of
20 fixed issues, three rounds, one tool after the other in turn. Peak memory is that of the server. File contents are in the page cache. Run it on an idle machine."""
import argparse, json, os, shutil, statistics, subprocess, tempfile, threading, time
from pathlib import Path


class Server:
    def __init__(self, command, at, home):
        env = dict(os.environ, HOME=str(home), XDG_CACHE_HOME=str(home / "cache"), XDG_DATA_HOME=str(home / "data"), CODARIS_HOME=str(home / "codaris"))
        self.at, self.number = at, 0
        self.process = subprocess.Popen([str(c) for c in command], cwd=at, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
        self.ask("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "speed", "version": "1"}})
        self.send({"jsonrpc": "2.0", "method": "notifications/initialized"})

    def send(self, message):
        self.process.stdin.write(json.dumps(message) + "\n")
        self.process.stdin.flush()

    def ask(self, method, params):
        self.number += 1
        self.send({"jsonrpc": "2.0", "id": self.number, "method": method, "params": params})
        for line in self.process.stdout:
            if line.startswith("{"):
                answer = json.loads(line)
                if answer.get("id") == self.number:
                    if "error" in answer or answer.get("result", {}).get("isError"):
                        raise SystemExit(f"{method}: {str(answer)[:300]}")
                    return answer["result"]
        raise SystemExit("the server ended")

    def peak(self):
        text = Path(f"/proc/{self.process.pid}/status").read_text()
        return next(int(row.split()[1]) / 1024 for row in text.split("\n") if row.startswith("VmHWM"))


class Codaris(Server):
    def __init__(self, exe, at, home):
        super().__init__([exe, "mcp", "--project", at], at, home)

    def search(self, text):
        return self.ask("tools/call", {"name": "codaris_context", "arguments": {"task": text}})


class Semble(Server):
    def __init__(self, exe, at, home):
        super().__init__([exe], at, home)

    def search(self, text):
        return self.ask("tools/call", {"name": "search", "arguments": {"query": text, "repo": str(self.at)}})


args = argparse.ArgumentParser()
for name in ("--codaris", "--semble", "--questions", "--out"):
    args.add_argument(name, type=Path, required=True)
args.add_argument("--hub", type=Path, help="Hugging Face cache with Semble's model")
args.add_argument("--others", default="", help="project whose reports are asked where a repository has none of its own")
args.add_argument("repositories", nargs="+", type=Path)
args = args.parse_args()
result = {}
for repository in args.repositories:
    own = args.questions / f"{repository.name}.json"
    asked = [one["text"].encode()[:8000].decode(errors="ignore") for one in json.loads((own if own.exists() else args.questions / f"{args.others}.json").read_text())][:20]
    with tempfile.TemporaryDirectory(prefix="speed-") as place:
        servers, rows = {}, {}
        for name, kind, exe in (("codaris", Codaris, args.codaris), ("semble", Semble, args.semble)):
            home = Path(place) / name
            home.mkdir()
            if name == "semble" and args.hub:
                shutil.copytree(args.hub, home / "cache/huggingface", symlinks=True)
            began = time.monotonic()
            server = servers[name] = kind(exe.resolve(), repository.resolve(), home)
            server.search("warm up")
            rows[name] = {"first_answer_s": round(time.monotonic() - began, 2), "ms": []}
        for _ in range(3):
            for text in asked:
                for name, server in servers.items():
                    began = time.monotonic()
                    server.search(text)
                    rows[name]["ms"].append(1000 * (time.monotonic() - began))
        for name, server in servers.items():
            all_ = sorted(rows[name].pop("ms"))
            rows[name] |= {"median_ms": round(statistics.median(all_), 1), "p95_ms": round(all_[int(0.95 * len(all_))], 1), "peak_mb": round(server.peak())}
            server.process.kill()
    result[repository.name] = {"questions": len(asked), **rows}
    print(repository.name, json.dumps(rows), flush=True)
args.out.write_text(json.dumps(result, indent=1))
